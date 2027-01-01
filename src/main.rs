mod activity;
mod browser;
mod cache;
mod config;
mod control;
mod diagnostics;
mod dpi;
mod exclusions;
mod methods;
mod platform;
mod proxy;
mod recovery;
mod report;
mod server;
mod service;
mod site_check;
mod star;
mod updater;
mod upstream;
mod verify;

use std::future;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::cache::DnsCache;
use crate::config::{Config, ProxyConfig};
use crate::control::{Command, Control};
use crate::dpi::DomainMatcher;
use crate::platform::ProxyGuard;
use crate::proxy::ProxyServer;
use crate::server::DnsServer;
use crate::upstream::DohPool;

#[derive(Debug, Parser)]
#[command(
    name = "viadns",
    about = "Ultra-fast local encrypted DNS resolver and DPI bypass proxy"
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

    /// Restrict TLS fragmentation to the built-in/custom bypass domain list only
    #[arg(long, default_value_t = false)]
    selective: bool,

    /// Extra domain suffixes to include when --selective is enabled (repeatable)
    #[arg(long)]
    bypass_domain: Vec<String>,

    /// Automatically configure and restore system HTTPS proxy while running
    #[arg(long, default_value_t = false)]
    system_proxy: bool,

    /// Explicit OS proxy target (e.g. Wi-Fi on macOS, gnome/kde6 on Linux); auto-detected if omitted
    #[arg(long)]
    service: Option<String>,

    /// Take commands from the owning app on stdin: "stop" keeps only a plain relay, EOF exits
    #[arg(long, hide = true, default_value_t = false)]
    control_stdin: bool,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Enable system HTTPS proxy pointing to viadns
    ProxyOn {
        #[arg(long)]
        service: Option<String>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
    /// Disable system HTTPS proxy
    ProxyOff {
        #[arg(long)]
        service: Option<String>,
    },
    /// Repair the system proxy if viadns died before restoring it
    Recover,
    /// Manage the background auto-start service (launchd / systemd --user / Windows Run)
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Run DoH, Discord DPI bypass, UDP/STUN, and system diagnostics
    Doctor,
    /// Find out why a site does not open
    Check {
        /// Address of the site, such as example.com or a full URL
        site: String,
    },
    /// Find out which bypass methods work on this network
    Methods {
        /// Site to test instead of Discord
        site: Option<String>,
    },
    /// Check that usually blocked sites open through the running viadns
    Verify,
    /// Manage sites that viadns leaves alone
    Exclude {
        #[command(subcommand)]
        action: ExcludeAction,
    },
    /// Open the GitHub page of viadns to give it a star
    Star {
        /// Count a successful start instead, and print `ask` once when it is time to ask
        #[arg(long, hide = true, default_value_t = false)]
        count_success: bool,
    },
    /// Show details for a problem report
    Report {
        /// More text to include, such as an error message
        #[arg(long, default_value = "", allow_hyphen_values = true)]
        details: String,
        /// Also open a prefilled issue on GitHub
        #[arg(long, default_value_t = false)]
        open: bool,
        /// Send this text to the developer instead of creating a report
        #[arg(
            long,
            value_name = "TEXT",
            allow_hyphen_values = true,
            conflicts_with_all = ["details", "open"]
        )]
        send: Option<String>,
    },
    /// Benchmark DoH upstream latency (warm steady-state RTT)
    Bench {
        /// Domain to resolve during the benchmark
        #[arg(long, default_value = "discord.com")]
        domain: String,
        /// Number of measured rounds per upstream
        #[arg(long, default_value_t = 5)]
        rounds: usize,
    },
    /// Check for or install the latest GitHub Release update
    Update {
        /// Only check if a newer version is available without downloading
        #[arg(long, default_value_t = false)]
        check: bool,
        /// Relaunch the tray/menu bar app after updating
        #[arg(long, default_value_t = false)]
        relaunch: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ExcludeAction {
    /// Leave a site and its subdomains alone
    Add { site: String },
    /// Use viadns for the site again
    Remove { site: String },
    /// Print the excluded sites
    List,
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Install and enable the OS auto-start entry
    Install {
        /// Extra arguments forwarded to viadns (pass after --)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Stop and remove the OS auto-start entry
    Uninstall,
    /// Print OS auto-start installation and runtime status
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    updater::cleanup_old_binaries();

    let cli = Cli::parse();

    // The apps show or read the output of these as it is, so it must not contain log lines.
    let default_level = match cli.command {
        Some(
            Commands::Check { .. }
            | Commands::Exclude { .. }
            | Commands::Report { .. }
            | Commands::Methods { .. }
            | Commands::Star { .. }
            | Commands::Verify,
        ) => "off",
        _ => "info",
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    tracing_subscriber::fmt().with_env_filter(filter).init();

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
            bypass_all: !cli.selective,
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
    let protects_system = cli.system_proxy && cfg.proxy.is_some();
    let dns_server =
        match DnsServer::bind(cfg.listen_addr, Arc::clone(&pool), Arc::clone(&cache)).await {
            Ok(server) => Some(server),
            // Apps only use the proxy, which resolves names itself.
            Err(err) if protects_system => {
                warn!(error = %format!("{err:#}"), "continuing without the local DNS server");
                None
            }
            Err(err) => return Err(err),
        };

    let mut proxy_guard = None;
    let proxy_task = match cfg.proxy {
        Some(proxy_cfg) => {
            // The port can only move when viadns tells the system about it.
            let listener = if cli.system_proxy {
                proxy::listen_on_free_port(proxy_cfg.listen_addr).await?
            } else {
                proxy::listen(proxy_cfg.listen_addr).await?
            };
            let addr = listener.local_addr()?;
            info!(%addr, chunk_size = proxy_cfg.chunk_size, "viadns DPI proxy listening");
            let matcher = DomainMatcher::new(proxy_cfg.bypass_all, proxy_cfg.bypass_domains);
            let server = ProxyServer::new(
                listener,
                pool,
                cache,
                Arc::new(matcher),
                proxy_cfg.chunk_size,
                exclusions::contains,
            );
            let relay_only = server.relay_only_switch();
            // Already answering when the system learns the address, and when a repair running at
            // the same time asks whether viadns is there.
            let task = tokio::spawn(server.run());
            if cli.system_proxy {
                let targets = platform::resolve_targets(cli.service.as_deref())?;
                proxy_guard = Some(ProxyGuard::enable(
                    &targets,
                    &addr.ip().to_string(),
                    addr.port(),
                )?);
            }
            Some((task, relay_only))
        }
        None => None,
    };

    let relay_only = proxy_task.as_ref().map(|(_, switch)| Arc::clone(switch));
    let mut control = Control::new(cli.control_stdin);
    let lifecycle = async {
        let mut shutdown = pin!(wait_for_shutdown());
        let command = tokio::select! {
            res = run_dns(dns_server) => return res,
            () = &mut shutdown => Command::Exit,
            command = control.next() => command,
        };
        // Restore while still listening, otherwise apps reconnect to a closed proxy port.
        if let Some(guard) = proxy_guard.as_mut() {
            guard.restore();
        }

        if let (Command::Stop, Some(relay_only)) = (command, relay_only) {
            // Apps started while protected keep using the proxy address until they restart.
            relay_only.store(true, Ordering::Relaxed);
            info!("protection off, relaying connections unchanged");
            tokio::select! {
                () = shutdown => {}
                () = async { while control.next().await != Command::Exit {} } => {}
            }
        }
        info!("shutting down");
        Ok(())
    };

    let result = if let Some((proxy_task, _)) = proxy_task {
        tokio::select! {
            res = proxy_task => res?,
            res = lifecycle => res,
        }
    } else {
        lifecycle.await
    };

    if let Some(guard) = proxy_guard.as_mut() {
        guard.restore();
    }

    result
}

async fn run_dns(server: Option<DnsServer>) -> Result<()> {
    match server {
        Some(server) => server.run().await,
        None => future::pending().await,
    }
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
        let _ = tokio::signal::ctrl_c().await;
    }

    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let mut ctrl_break = windows::ctrl_break().ok();
        let mut ctrl_close = windows::ctrl_close().ok();
        let mut ctrl_shutdown = windows::ctrl_shutdown().ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(s) = ctrl_break.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(s) = ctrl_close.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(s) = ctrl_shutdown.as_mut() {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn handle_command(cmd: Commands, upstreams: &[String], dpi_chunk_size: usize) -> Result<()> {
    match cmd {
        Commands::ProxyOn {
            service,
            host,
            port,
        } => {
            let target = platform::resolve_target(service.as_deref())?;
            platform::set_https_proxy(&target, &host, port)?;
            info!(%target, %host, port, "enabled system HTTPS proxy");
            Ok(())
        }
        Commands::ProxyOff { service } => {
            let target = platform::resolve_target(service.as_deref())?;
            recovery::turn_off(&target)?;
            info!(%target, "disabled system HTTPS proxy");
            Ok(())
        }
        Commands::Recover => recovery::recover(),
        Commands::Service { action } => match action {
            ServiceAction::Install { args } => {
                let path = service::install(&args)?;
                info!(entry = %path.display(), "installed auto-start service");
                Ok(())
            }
            ServiceAction::Uninstall => {
                service::uninstall()?;
                info!("uninstalled auto-start service");
                Ok(())
            }
            ServiceAction::Status => {
                println!("{}", service::status()?);
                Ok(())
            }
        },
        Commands::Doctor => diagnostics::run_doctor(upstreams, dpi_chunk_size).await,
        Commands::Check { site } => site_check::run(&site, upstreams, dpi_chunk_size).await,
        Commands::Exclude { action } => {
            match action {
                ExcludeAction::Add { site } => println!("{}", exclusions::add(&site)?),
                ExcludeAction::Remove { site } => println!("{}", exclusions::remove(&site)?),
                ExcludeAction::List => {
                    for site in exclusions::list() {
                        println!("{site}");
                    }
                }
            }
            Ok(())
        }
        Commands::Methods { site } => methods::run(site.as_deref(), upstreams).await,
        Commands::Verify => verify::run().await,
        Commands::Star { count_success } => {
            if count_success {
                star::count_success()
            } else {
                star::open_page()
            }
        }
        Commands::Report {
            details,
            open,
            send,
        } => match send {
            Some(text) => report::send(&text).await,
            None => report::run(&details, open, upstreams).await,
        },
        Commands::Bench { domain, rounds } => {
            diagnostics::run_bench(upstreams, &domain, rounds).await
        }
        Commands::Update { check, relaunch } => {
            if check {
                updater::run_check().await
            } else {
                updater::run_update(relaunch).await
            }
        }
    }
}
